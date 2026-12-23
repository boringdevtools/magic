# voice (`vo`): speech in your own voice, for videos (spike + plan)

> For agentic workers: implement task by task with superpowers:subagent-driven-development or superpowers:executing-plans.

**Languages:** English and German (confirmed by the owner). Likeness to the speaker decides; speed and size come second.
**Goal:** `magic voice say script.md -o talk.wav` turns a text into a narration in the owner's own voice, fully local.
**Architecture:** a Rust subcommand does samples, chunking, cache, joining and loudness. A small embedded Python worker, run in a pinned `uv` environment, only turns one chunk of text into one WAV.
**Model:** ZONOS3-Mini (Zyphra, Apache-2.0 weights, 43 languages, 44.1 kHz), Hugging Face repo `Zyphra/ZONOS3-Mini-hf` at `e39d30df560125d9c434acd5cb0e83e4c2d64e0d`.

## Spike results (2026-12-23)

Machine: 4 vCPU Xeon 2.3 GHz with AMX, 15 GB RAM, no GPU. References: 12-14 s from two LibriTTS (en) and two MLS (de) speakers.
Similarity = ECAPA cosine against the mean of 12 held-out clips of the same speaker. Real held-out clips score 0.84-0.92 on this scale, different speakers -0.02 to 0.28. WER = whisper large-v3-turbo. Mean over 4 speakers, one 55-word paragraph each; RTF = seconds of work per second of audio.

| Model and runtime                       | Similarity           | WER     | RTF (CPU)         | Peak RAM | Download | Rate     |
| --------------------------------------- | -------------------- | ------- | ----------------- | -------- | -------- | -------- |
| **ZONOS3-Mini, Python, guidance 3.0**   | **0.84** (0.83-0.85) | 0 %     | **1.1** (one run) | 3.0 GB   | 2.4 GB   | 44.1 kHz |
| ZONOS3-Mini, Python, guidance 2.0       | 0.83 (0.78-0.85)     | 0-1.8 % | **1.0**           | 3.3 GB   | 2.4 GB   | 44.1 kHz |
| ZONOS3-Mini, llama.cpp Q8 (no guidance) | 0.78 (0.70-0.83)     | 0-1.8 % | 1.4               | 2.7 GB   | 2.0 GB   | 44.1 kHz |
| Qwen3-TTS 0.6B, Python                  | 0.84                 | 0 %     | 3.9               | 4.1 GB   | 2.5 GB   | 24 kHz   |
| Qwen3-TTS 1.7B, Python                  | 0.81                 | 0 %     | 5.3               | 6.0 GB   | 4.5 GB   | 24 kHz   |
| Chatterbox Multilingual V3, Python      | 0.83                 | 0-1.8 % | 4.1               | 6.9 GB   | 3.2 GB   | 24 kHz   |
| VoxCPM2, Python, with transcript        | 0.83 (0.78-0.86)     | 0-3.6 % | 4.4               | 11.3 GB  | 5.0 GB   | 48 kHz   |
| VoxCPM2, Python, sample only            | 0.77 (0.68-0.82)     | 0 %     | 3.2               | 11.3 GB  | 5.0 GB   | 48 kHz   |
| VoxCPM2, llama.cpp Q8                   | -                    | -       | about 55          | 5.8 GB   | 3.6 GB   | 48 kHz   |

Long text (190 words, about 1 minute; ZONOS3-Mini Python with guidance 2.0):

| Run                                             | Similarity en / de   | WER en / de | RTF  |
| ----------------------------------------------- | -------------------- | ----------- | ---- |
| ZONOS3-Mini Python, chunks of <= 220 characters | 0.81 / 0.86          | 0 / 0 %     | 0.95 |
| ZONOS3-Mini Python, one pass                    | 0.79 / 0.84          | 1.0 / 0 %   | 0.93 |
| ZONOS3-Mini llama.cpp, one pass                 | cut off after 33.5 s | 50 / 57 %   | -    |
| Qwen3-TTS 1.7B, one pass                        | 0.82 / 0.86          | 0 / 0 %     | 5.0  |
| VoxCPM2, one pass                               | 0.84 / 0.77          | 1.0 / 0 %   | 3.8  |

Other findings:

- With AMX and AVX-512 switched off (a normal laptop CPU), ZONOS3-Mini runs at RTF 0.73 in float32 (6.5 GB peak) but 2.7 in bf16 (2.8 GB). Use float32. VoxCPM2 did not finish a paragraph (about 17 s) within 280 s there, model load included.
- The same seed, text and voice gave identical samples twice, so a chunk cache is safe.
- Loudness differs by up to 17 LU between takes (-17 to -34 LUFS). Every chunk needs its own level match before joining.
- Chatterbox in llama.cpp did not finish one sentence in 2 minutes, and its server ran out of memory at the default context size.

Reference recording (ZONOS3-Mini, one English and one German speaker):

| Reference | 3 s         | 6 s         | 13 s        | 30 s        | 60 s        | noise at 15 dB SNR | clipped     | echo        |
| --------- | ----------- | ----------- | ----------- | ----------- | ----------- | ------------------ | ----------- | ----------- |
| en / de   | 0.71 / 0.72 | 0.76 / 0.80 | 0.78 / 0.83 | 0.79 / 0.85 | 0.78 / 0.86 | 0.73 / 0.79        | 0.62 / 0.84 | 0.79 / 0.84 |

Cross-language (ZONOS3-Mini, guidance 2.0, 13 s reference; the paragraph in the other language):

| Speaker (reference -> text)       | en7729 en -> de | en3570 en -> de | de278 de -> en | de8223 de -> en |
| --------------------------------- | --------------- | --------------- | -------------- | --------------- |
| Similarity, own language -> other | 0.78 -> 0.54    | 0.83 -> 0.67    | 0.84 -> 0.73   | 0.85 -> 0.85    |
| WER in the other language         | 0 %             | 0 %             | 0 %            | 17.5 %          |

It speaks the other language, but likeness falls from 0.83 to 0.70 on average, and for one speaker whisper got 17.5 % of the words wrong. So `add` keeps **one reference per language**. Part of the drop may come from the metric itself, which is also sensitive to language.

These metrics do not measure how natural the speech sounds, and nobody has listened to the samples yet. The owner's ear decides (task 6).

## Decision

**ZONOS3-Mini in a Python worker, installed by `uv`, CPU only.** On likeness it ties with the best models tested (0.84; Qwen3-TTS 0.6B 0.84, Chatterbox 0.83, VoxCPM2 with transcript 0.83), so there is no stronger model to offer as a quality option. The differences are smaller than the spread between speakers (one seed each). It is also 3 to 5 times faster, close to real time without a GPU, needs no transcript of the sample, and its license allows commercial video. The install is one tool (`uv`), a 1.0 GB environment and a 2.4 GB model. CPU only keeps the install the same everywhere; at this speed a GPU is not worth a 3 GB CUDA install.

**Fallback: VoxCPM2** (`openbmb/VoxCPM2`, Apache-2.0, 48 kHz) if the owner does not like the sound of ZONOS3-Mini. It needs a GPU (vendor: about 8 GB VRAM) and the transcript of the sample. It would replace the worker; there is no plugin system.

Rejected:

- llama.cpp for ZONOS3-Mini: no Python and packaged everywhere, but it rejects `cfg_scale` for this model (0.78 instead of 0.84) and encodes the voice again on every request (about 10 s). Best future runtime once guidance works.
- audio.cpp: lists GGUFs for most of these models; **not tested**, its GitHub repository was not accessible from this session.
- Qwen3-TTS, Chatterbox: 4 to 5 times slower, 24 kHz; Chatterbox also puts a watermark in every output.
- OmniVoice: weights are CC-BY-NC (code Apache-2.0), so no commercial video. The missing license tag hid this.
- Ming-3.0-tts 0.5B: MIT, en and de, but installs from a Git checkout; not tested.
- Caramel-2: English only. Maya 2: Indian languages and English.
- Fish Audio, Higgs, Breeze, Gradium Phonon multilingual, VoxTream: non-free or non-commercial licenses.
- Fine-tuning (on paper): VoxCPM2 documents LoRA from 5-10 minutes of audio, with a GPU. Zero-shot already reaches 0.83-0.85 where real speech reaches 0.84-0.92, so it is not worth the effort now.

## CLI contract

`magic voice` = `magic vo` = symlink `vo` (not `say`: macOS has it).

```
magic voice setup [--force]                     install environment + model (asks y/N with sizes; --yes)
magic voice add <name> [<audio>] --lang en|de [--force] [--yes]   record from the mic, or import a file
magic voice list [--json]                       name, languages, length, default
magic voice rm <name> [--lang en|de] [--yes]
magic voice say [<text>|-f <file>|-] [-o out.wav] [--voice N] [--lang L] [--speed 1.0] [--redo 3,5] [--json]
magic voice config [--init]
```

- `add`: name `[a-z0-9_-]{1,32}`. First line: `Only add your own voice, or a voice you have permission to use.` then `y/N` or `--yes`. Without a file it shows a 35 s text in that language and records until Enter. A voice holds one sample per language; `add me --lang de` after `add me --lang en` adds the second one, and `add` suggests it. It never overwrites the sample of that language without `--force`. The first voice becomes the default.
- `say`: text from the argument, `-f`, or stdin (`-`, or no argument and stdin is not a tty). Default output `./<first words>.wav`, never overwritten (`-2`, ...); an explicit `-o` is overwritten. Chunks and progress go to stderr as `[3/12] 11.2s  The first version was...` (`cached` when reused); stdout has only the path, or with `--json` `{"path","seconds","voice","lang","chunks":[{"n","text","seconds","cached","warning"}]}`.
- `--redo 3,5`: new take for these chunk numbers of the same text; everything else comes from the cache. The new take is remembered.
- `--lang`: `en` or `de` (anything else = exit 2); `en` maps to the worker's `en_us`. Default: `guess_lang` on the whole script (counts common en/de words and umlauts; a tie = the voice's first language). The sample of that language is used; if the voice has only the other one, it is used with a warning: `no German sample for "me": likeness will be lower, run magic voice add me --lang de`.
- Exit codes: 0 ok, 1 error, 2 usage, 3 not set up or no such voice (message names the command to run), 4 sample rejected by the checks.

## Files and paths

| Path                                                          | Content                                                                                                             |
| ------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| `$XDG_CONFIG_HOME/magic/voice.toml`                           | config                                                                                                              |
| `$XDG_DATA_HOME/magic/voice/voices/<name>/<en\|de>/`          | `sample.wav` (44.1 kHz mono s16), `voice.json` `{v,lang,seconds,created}`, `embedding.json` (written by the worker) |
| `$XDG_DATA_HOME/magic/voice/venv`, `.../hf`, `.../setup.json` | Python 3.12 environment, model (`HF_HOME`), installed worker + model revision                                       |
| `$XDG_CACHE_HOME/magic/voice/chunks/<key>.wav`, `takes.json`  | chunk cache (pruned to 1 GB, oldest first) and takes                                                                |

Directories 0700, files 0600. `say` sets `HF_HUB_OFFLINE=1` and `HF_HUB_DISABLE_TELEMETRY=1`: only `setup` uses the network, and no sample is ever sent.

Config `voice.toml` (parsed key by key like `transcribe.toml`; bad value = one stderr line, default kept):
`voice = ""` (default voice), `lufs = -16.0` (-30 to -9), `guidance = 2.0` (1 to 4), `pause = 0.3` and `paragraph_pause = 0.7` (0 to 5 s), `threads` (default: the machine's), `recorder = "auto"`.

Code, all in `crates/magic`:

| File                                                                              | Responsibility                                                                                                                                        |
| --------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| `src/cmd/voice.rs`                                                                | argument parsing, subcommands, `facts()` for doctor                                                                                                   |
| `src/cmd/voice/config.rs`                                                         | `parse(&str) -> (Config, Vec<String>)`, `TEMPLATE`, paths                                                                                             |
| `src/cmd/voice/text.rs`                                                           | pure: `guess_lang(&str) -> Option<Lang>`, `chunks(&str) -> Vec<Chunk>`, `struct Chunk { text: String, end: End }`, `enum End { Sentence, Paragraph }` |
| `src/cmd/voice/audio.rs`                                                          | pure: 16-bit WAV read/write, `check(&[i16], rate) -> Report`, `level(&[i16]) -> gain`, `join(...)`; no new crate                                      |
| `src/cmd/voice/cache.rs`                                                          | `key(...) -> String` (sha256), takes, prune                                                                                                           |
| `src/cmd/voice/worker.rs`                                                         | spawn the worker, JSON lines protocol                                                                                                                 |
| `src/cmd/voice/setup.rs`                                                          | uv, environment, model download                                                                                                                       |
| `src/cmd/voice/worker.py`, `requirements-{linux-x64,linux-arm64,macos-arm64}.txt` | embedded with `include_str!`                                                                                                                          |
| `tests/it/voice.rs`                                                               | integration with fakes                                                                                                                                |

**Worker protocol** (`<venv>/bin/python -I worker.py`, one process per `say`, stdin/stdout JSON lines, logs on stderr):

```
-> {"model":"<dir>","sample":"…/sample.wav","embedding":"…/embedding.json","threads":4,"guidance":2.0}
<- {"ready":true}
-> {"n":3,"text":"…","lang":"en_us","seed":1,"speed":1.0,"out":"…/<key>.wav.part"}
<- {"n":3,"seconds":11.2}   or   {"n":3,"error":"…"}
```

Worker core, as tested: `AutoModel.from_pretrained(dir, trust_remote_code=True, dtype=torch.float32)`, `embed_speaker(wav, sr)` once per sample, then `generate(text, speaker_embedding=emb, seed=seed, speaker_cfg_scale=guidance, language=lang)`. `speed` maps to `condition_values={"speaking_rate": 15.0 * speed}` and is left out at 1.0 (tried once at 1.3: 3.2 s instead of 5.9 s, all words present).

**The end of a take is decided without guidance.** Guidance also boosts the end-of-audio token, so takes stopped before the last words. Measured on two paragraphs, 3 seeds each: the end was missing in 4 of 6 takes at 3.0 and 1 of 6 at 2.0; a short last sentence was dropped whole, which the characters-per-second check cannot see. `worker.py` replaces the end token's probability with the value of the conditional branch (it patches `_sample_row` of the pinned model code): 0 of 6 missing. Speech codes are still guided.

**Pipeline of `say`:** strip Markdown markers (`#`, `*`, backticks, link targets, code blocks) for `.md` files; split at blank lines, then sentences; pack sentences to <= 220 characters; split a longer sentence at `;`, `:`, `,`, then at a space. No split after `z.B.`, `d.h.`, `Dr.`, `e.g.`, `i.e.`, `Mr.`, single letters or digits followed by a dot. Per chunk: cache or worker, bring the RMS of the voiced 20 ms frames to -20 dBFS, then trim silence at both ends (< -50 dBFS) to 50 ms, add the pause, join. Last: `ffmpeg loudnorm` in two passes (`I=<lufs>:TP=-1.5:LRA=11`), 48 kHz mono s16.
A chunk outside 7-30 characters per second is suspicious: retry once with the next seed, then keep it with a warning that names `--redo <n>`. The spike measured 14-20.

**Cache key:** sha256 of model revision, worker.py hash, sample hash, guidance, lang, speed, seed and chunk text. Seed = 1 + take. Takes are keyed by the same hash without the seed.

**Sample checks (`add`):** import and recording go through `ffmpeg -ac 1 -ar 44100 -c:a pcm_s16le`, no denoise.

| Check                                                                                       | Result                                  |
| ------------------------------------------------------------------------------------------- | --------------------------------------- |
| shorter than 10 s; or RMS below -45 dBFS                                                    | exit 4                                  |
| more than 0.1 % of samples at full scale (>= 0.99)                                          | exit 4 "clipped: lower the input level" |
| shorter than 25 s; or quiet frames (10th percentile) less than 25 dB below loud ones (90th) | warning                                 |
| longer than 60 s                                                                            | keep the first 60 s, note               |

`--force` keeps a rejected sample.

**Advice printed by `add` and in the docs:** record 30 s (more gains almost nothing, 6 s is clearly worse). Read in the tone you want in the video. Quiet room, microphone 15-20 cm away; light echo is less harmful than noise. Keep peaks below full scale: clipping was the worst fault. One voice only, no music. Record one sample in English and one in German.

**`magic doctor` section `vo (voice)`**, shown when the voice data directory or `voice.toml` exists; pure `voice_lines(&Facts, have, pm)`: `uv` (fix: package or `curl` installer page), `ffmpeg`, recorder (parecord/pw-record), environment + model match this version (fix: `magic voice setup`), number of voices + default (fix: `magic voice add <name>`).

## Tests

No model, network or microphone in CI. `tests/it/voice.rs` follows `tests/it/transcribe.rs`: fake `uv`, `parecord` and `ffmpeg` scripts on PATH, and `MAGIC_VOICE_WORKER=<script>` replaces the Python worker with one that speaks the protocol and writes a sine WAV whose length depends on the text. Text, audio, cache and config are pure unit tests.

## Tasks

Each task: write the named tests, see them fail, implement, `cargo test -p magic voice`, `cargo clippy -p magic`, commit.

- [x] **1. Text and config.** `voice/{text,config}.rs`, `cmd/mod.rs`. Tests: `packs_sentences_to_220`, `keeps_abbreviations` (`z.B.`, `Dr.`, `3.5`), `splits_long_sentence_at_comma_then_space`, `paragraph_end_marked`, `markdown_stripped`, `empty_text_is_no_chunks`, `unicode_never_split_inside_char`, `guesses_en_de_and_tie`, `bad_config_values_keep_defaults`.
- [x] **2. Audio and cache.** `voice/{audio,cache}.rs`. Tests: `wav_round_trip`, `rejects_non_pcm16`, `check_clipped`, `check_short_and_silent`, `check_noise_warns`, `levels_two_chunks_to_same_rms`, `silence_is_not_amplified`, `join_inserts_pauses`, `key_changes_with_every_input`, `take_changes_only_that_chunk`, `prune_oldest_first`.
- [x] **3. Voices.** `voice.rs` (`add`, `list`, `rm`, `config`), `main.rs` (subcommand, alias `vo`), `update.rs` `ALIASES` (16 -> 17, and the list in its test). Reuse the recorder choice of `transcribe/state.rs`. Tests in `tests/it/voice.rs`: import, second language keeps the first, permission text without `--yes` and no tty = exit 2, clipped file = exit 4, no overwrite, modes 0600/0700, name `../x` = exit 2, interrupted recording leaves no voice.
- [x] **4. Setup and worker.** `voice/{setup,worker}.rs`, `worker.py`, the three requirements files. Setup: `uv venv --python 3.12`, `uv pip sync --torch-backend cpu --require-hashes`, then the pinned model through `huggingface_hub.snapshot_download`; build beside the old environment and swap at the end; check 6 GB free first. Requirements come from `torch==2.9.1 transformers==5.27.1 zyphra-textnorm==0.4.3 soundfile==0.14.0` with `uv pip compile --torch-backend cpu --python-version 3.12 --python-platform <x86_64-manylinux_2_28|aarch64-manylinux_2_28|aarch64-apple-darwin> --generate-hashes` (all three resolve). Tests: exact `uv` arguments, failed sync leaves the old environment, worker error line, worker crash shows its last stderr lines, Intel Mac = clear "not supported".
- [x] **5. `say` and doctor.** `voice.rs`, `doctor.rs`, `README.md`, `site/pages/docs.md`, `docs/agents/project.md`. Tests: second run spawns no worker, `--redo 2` renders one chunk, German text picks the German sample, missing sample warns and uses the other, one failed chunk = exit 1 and the finished chunks stay cached, `--json` shape, stdin, `-o` into a missing directory fails before rendering, offline variables set, `voice_lines` rows.
- [ ] **6. Manual check with the owner** (not CI): `setup` on the real machine, a 30 s sample per language, a 2-minute script in each, listen, compare with VoxCPM2 only if it disappoints. Record numbers here.

Later, only if wanted: palette mode, subtitles from chunk times, llama.cpp runtime.

## Review focus

1. A script with URLs, code, emoji or a chunk without letters: skip chunks with nothing to say, never fail the whole run (task 5).
2. Ctrl+C during a long run: the worker stops, no `.part` file is used later, finished chunks are reused (task 5).
3. A voice re-added under the same name: old embedding and cached chunks are not used (sample hash, task 2).
4. Two `say` runs at once: unique `.part` names and atomic rename (task 2).
5. A German script with many English terms, or the reverse: `guess_lang` runs on the whole script, never per chunk, and `--lang` wins (task 1).

## Deviations

- `add --force` does not keep a rejected sample when that language already has one: the old sample stays (exit 4). Run `magic voice rm <name> --lang <lang>` first to force-keep a rejected one.
- A chunk has at least 50 characters: a heading joins the text after it (so there is no paragraph pause between them), a short rest joins the text before it, and a chunk can then exceed 220. A whole text below 50 characters prints a warning. Reason: see "Review run".
- `add` from the microphone shows the advice and the text before it asks `Start the recording?`, and checks ffmpeg and the recorder first. On a Mac without parecord or pw-record, ffmpeg records (`avfoundation`).
- `-o` accepts only `.wav`; a text argument that is the name of a file is an error that names `-f`. If the language is not clear, a note says which one is used.
- Emoji and `http(s)://` are removed (the model reads "Emoji Konfettibombe" and "h t t p s doppelpunkt"). In `.md` files, list items end with a period, `1.` becomes `1:` (else "erste"), table rows become sentences, and HTML comments and rules are dropped.
- The second take of a chunk with an odd pace is kept only if its pace is closer to normal speech.

## Real run (2026-12-23, built binary, temporary HOME)

Same machine as the spike. One LibriTTS speaker (en) and one MLS speaker (de), 31 s samples, default config (guidance 3.0). Scripts: 179 English and 159 German words with paragraphs (7 chunks each).

| What                                 | Result                                                                                     |
| ------------------------------------ | ------------------------------------------------------------------------------------------ |
| `setup`                              | 44 packages (944 MB) and the model (2.3 GB); a second run with everything cached takes 2 s |
| 4 s text                             | 13-29 s wall, model load included                                                          |
| English script (69.7 s audio)        | 101 s wall (RTF 1.45), peak 6.5 GB                                                         |
| German script (80.8 s audio)         | 120 s wall (RTF 1.49), peak 6.7 GB                                                         |
| Same command again                   | 3 s, no worker, identical file                                                             |
| `--redo` of one chunk                | 26-33 s, the other chunks from the cache                                                   |
| Loudness, ebur128                    | -16.0 (en) and -16.7 (de) LUFS, true peak -1.4 to -1.5 dBFS, no full-scale sample          |
| Words, whisper large-v3-turbo        | 0.0 % wrong (German), 0.0-0.6 % (English)                                                  |
| Likeness (ECAPA), guidance 3.0 / 2.0 | en 0.79 / 0.80, de 0.88 / 0.88; real held-out clips 0.70 and 0.87, another speaker 0.2     |

Guidance 3.0 is as good as 2.0 on the 1-minute scripts, not better. **The default is 2.0**: the owner listened to the spike clips at 2.0 and approved the sound. The patched worker at 2.0, every chunk of both scripts with 5 seeds (70 takes): no take lost its last words; whisper word errors 0.00 % (en, 895 words) and 0.13 % (de, 795 words). None ran far too long either (slowest 8.8 characters per second); the shortest chunk in these scripts is 33 characters, so very short takes are not covered.

A take that still ends early is mostly not caught by the pace check: the cut takes ran at about 14 characters per second, inside the normal 8.8-15.3 of these 70 takes, so no limit can tell them apart. The check only catches gross failures; listen, and use `--redo`.

The measurements above and in the table were made at 3.0. These likeness numbers use other held-out clips than the spike, so compare them only with each other.

Found by this run and fixed: the early end of takes (above); the silence trim cut a soft last syllable of a quiet take, so a chunk is now levelled before it is trimmed.

Whisper repeats or skips a sentence now and then on the joined file (with `condition_on_previous_text` on); the audio itself was checked for those places.

## Review run (2026-12-23, real model, guidance 3.0)

Raw length in seconds of the same short text with seeds 1, 2, 3 (one LibriSpeech and one MLS speaker). Above about 1 s per 12 characters the model added invented words.

| Characters | German           | English        |
| ---------- | ---------------- | -------------- |
| 12-14      | 13.3, 10.9, 12.2 | 6.5, 3.3, 10.9 |
| 20-22      | 7.6, 11.4, 13.8  | 6.9, 1.7, 5.8  |
| 27-29      | 10.0, 8.1, 6.9   | 6.5, 5.4, 3.1  |
| 31-35      | 9.4, 9.9, 9.7    | 7.8, 3.4, 2.7  |
| 41-46      | 4.3, 4.3, 4.4    | 3.7, 2.6, 2.9  |
| 54-57      | 6.7, 4.8, 5.2    | 3.8, 3.9, 3.6  |

The one-word chunk "Einleitung." took 7-14 s with guidance 2.0 and 3.0, with and without the `_sample_row` patch, and 4-7 s without guidance: it is the model, not the worker. After the 50-character rule, whisper found the headings, dates, amounts and lists of a German and an English test script; very short sentences in a row (`No cloud. Fully local.`) still got a stray word in about 1 of 4 takes, which the pace check does not see: listen, then `--redo`.

## Risks and unverified points

- No listening test with the owner's own voice yet (the spike clips at guidance 2.0 were approved); accent, intonation and pronunciation of names are unknown. Only en and de were measured, with audiobook readers.
- Not run: macOS, ARM, GPU, real microphone, AMD CPUs, scripts longer than 81 s of audio, `--redo` or `add` from a real tty.
- On this machine a `say` needs about 1.5 s per second of audio (the spike's RTF 1.0 was at guidance 2.0 with the model already loaded).
- `trust_remote_code` runs Python from the model repository. The revision is pinned, and a search of its two Python files found no network, process or `eval` use. Both files (configuration_zonos3.py, modeling_zonos3.py, 1760 lines) were read completely at e39d30df: imports are torch, transformers, stdlib, safetensors and optional zyphra_textnorm; no network, process, eval or environment access; files are read only through from_pretrained/cached_file of the model repo. Transformers has a native port that is not in a PyPI release yet (checked 5.27.1); switch when it is.
- The model is six weeks old. Pinning protects against changes, not against a deleted repository; `setup` keeps the download.
- Memory peak of 6.7 GB in float32: on machines with less than 8 GB `setup` warns.
- The spike ran torch 2.9.1 from the CPU index; security updates need new requirements files and a worker hash change, which also empties the cache.
