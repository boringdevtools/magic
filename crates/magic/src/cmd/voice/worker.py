"""The `magic voice` worker: one chunk of text to one WAV file.

Run as `python -I worker.py`. JSON lines on stdin and stdout, logs on stderr:

  -> {"model": dir, "sample": wav, "embedding": json, "threads": 4, "guidance": 3.0}
  <- {"ready": true}
  -> {"n": 3, "text": "...", "lang": "en_us", "seed": 1, "speed": 1.0, "out": "x.wav.part"}
  <- {"n": 3, "seconds": 11.2}  or  {"n": 3, "error": "..."}
"""

import collections
import hashlib
import json
import os
import sys
import tempfile
import traceback

# UTF-8 bytes per second at speed 1.0, the unit of the model's `speaking_rate`.
SPEAKING_RATE = 15.0


def speaker(model, config):
    """The embedding of the voice sample, from the cache file while the sample is the same."""
    import soundfile
    import torch

    with open(config["sample"], "rb") as f:
        sample = hashlib.sha256(f.read()).hexdigest()
    key = {"sample": sample, "model": os.path.basename(config["model"])}
    path = config["embedding"]
    try:
        with open(path, encoding="utf-8") as f:
            cached = json.load(f)
        if all(cached[k] == v for k, v in key.items()):
            return torch.tensor(cached["embedding"], dtype=torch.float32)
    except (OSError, ValueError, KeyError, TypeError):
        pass
    wav, rate = soundfile.read(config["sample"], dtype="float32")
    embedding = model.embed_speaker(torch.from_numpy(wav), rate)
    # A new file with mode 0600, renamed into place.
    fd, part = tempfile.mkstemp(dir=os.path.dirname(path), suffix=".part")
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        json.dump(dict(key, embedding=embedding.tolist()), f)
    os.replace(part, path)
    return embedding


def end_from_conditional(model):
    """Let only the conditional branch decide when a take ends.

    Speaker guidance also scales the end-of-audio token, so takes stopped before the last
    words. This patches a function of the model's code, whose revision is pinned.
    """
    import torch
    import torch.nn.functional as F

    mod = sys.modules[type(model).__module__]
    # An AttributeError here ends the worker: better than cut takes.
    orig = mod._sample_row
    # `generate_rows` runs the lm for the conditional then the unconditional branch each step.
    calls = collections.deque(maxlen=2)
    model.lm.register_forward_hook(lambda m, i, o: calls.append(o[-1].float()))

    def sample(logits, s, history, generated, **kw):
        stop, size = kw["stop"], kw["codebook_size"]
        cond = calls[0]
        p = F.log_softmax(cond[:, : size + 1], -1)[:, stop].exp().clamp(max=0.999999)
        logits = logits.clone()
        logits[:, stop] = torch.logsumexp(logits[:, :size], -1) + torch.log(p / (1 - p))
        return orig(logits, s, history, generated, **kw)

    mod._sample_row = sample


def render(model, embedding, guidance, request):
    """Write the WAV of one request and return its length in seconds."""
    import soundfile
    import torch

    speed = request["speed"]
    extra = {} if speed == 1.0 else {"condition_values": {"speaking_rate": SPEAKING_RATE * speed}}
    with torch.no_grad():
        take = model.generate(
            request["text"],
            speaker_embedding=embedding,
            seed=request["seed"],
            speaker_cfg_scale=guidance,
            language=request["lang"],
            **extra,
        )
    wav = take.waveform.numpy()
    soundfile.write(request["out"], wav, take.sampling_rate, format="WAV", subtype="PCM_16")
    return len(wav) / take.sampling_rate


def main():
    # Only the protocol goes to the real stdout; everything else that prints goes to stderr.
    protocol = os.fdopen(os.dup(1), "w", encoding="utf-8")
    os.dup2(2, 1)
    sys.stdout = sys.stderr
    os.umask(0o077)
    # Set before the imports below read them: nothing here uses the network.
    os.environ.update(HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1", HF_HUB_DISABLE_TELEMETRY="1")

    def send(message):
        protocol.write(json.dumps(message) + "\n")
        protocol.flush()

    # Bytes, so that the locale does not matter: json reads them as UTF-8.
    lines = sys.stdin.buffer
    config = json.loads(lines.readline())

    import torch
    from transformers import AutoModel

    torch.set_num_threads(config["threads"])
    model = AutoModel.from_pretrained(
        config["model"],
        trust_remote_code=True,
        dtype=torch.float32,
        local_files_only=True,
    )
    model.eval()
    if config["guidance"] != 1:
        end_from_conditional(model)
    embedding = speaker(model, config)
    send({"ready": True})

    for line in lines:
        request = json.loads(line)
        try:
            seconds = render(model, embedding, config["guidance"], request)
        except Exception as error:
            traceback.print_exc()
            send({"n": request["n"], "error": f"{type(error).__name__}: {error}"})
        else:
            send({"n": request["n"], "seconds": seconds})


if __name__ == "__main__":
    main()
