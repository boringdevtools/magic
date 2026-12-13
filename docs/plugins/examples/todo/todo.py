#!/usr/bin/env python3
"""todo: palette plugin, protocol v1 (JSON lines on stdin/stdout, logs on stderr).

Data: <hello.dirs.data>/todo.json, a list of {"id": str, "text": str, "done": bool}.
"""
import json
import os
import sys

DATA = None  # path of todo.json, set on hello


def send(msg):
    sys.stdout.write(json.dumps(msg, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def load():
    try:
        with open(DATA, encoding="utf-8") as f:
            return json.load(f)
    except FileNotFoundError:
        return []


def save(todos):
    os.makedirs(os.path.dirname(DATA), exist_ok=True)
    tmp = DATA + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(todos, f, indent=1)
    os.replace(tmp, DATA)


def row(t):
    r = {
        "id": t["id"],
        "title": t["text"],
        "subtitle": "done" if t["done"] else "open",
        "preview": True,
        "actions": [
            {"id": "toggle", "title": "Toggle done", "key": "ctrl+d"},
            {
                "id": "delete",
                "title": "Delete",
                "key": "ctrl+shift+d",
                "confirm": "Delete this todo?",
                "destructive": True,
            },
        ],
    }
    if t["done"]:
        r["badge"] = {"text": "done", "tone": "ok"}
    return r


def query(m):
    rows = [row(t) for t in load()]
    send({"type": "items", "id": m["id"], "items": rows, "more": False,
          "empty_text": "No todos: run “Add a todo” from the root search"})


def preview(m):
    t = next((t for t in load() if t["id"] == m["item"]), None)
    if t is None:
        send({"type": "error", "id": m["id"], "message": "no such todo"})
        return
    send({"type": "preview", "id": m["id"], "item": m["item"], "title": t["text"],
          "format": "kv", "text": "", "kv": [["state", "done" if t["done"] else "open"],
                                            ["id", t["id"]]]})


def action(m):
    todos = load()
    act, item, inputs = m["action"], m.get("item"), m.get("inputs", {})
    if act == "add" and "text" not in inputs:
        # Ask the host for input; it answers with the same action plus inputs.
        send({"type": "prompt", "id": m["id"], "title": "Add a todo", "action": "add",
              "steps": [{"name": "text", "label": "Todo", "kind": "text",
                         "placeholder": "What needs doing?"}]})
        return
    if act == "add":
        new_id = str(max([int(t["id"]) for t in todos] + [0]) + 1)
        todos.append({"id": new_id, "text": inputs["text"].strip(), "done": False})
        save(todos)
        send({"type": "effect", "do": "refresh", "mode": "todo.todo"})
        send({"type": "done", "id": m["id"], "toast": "added"})
        return
    t = next((t for t in todos if t["id"] == item), None)
    if t is None:
        send({"type": "error", "id": m["id"], "message": "no such todo"})
        return
    if act == "default":  # Enter: copy the text, then hide the palette
        send({"type": "effect", "do": "copy", "text": t["text"]})
        send({"type": "effect", "do": "hide"})
        send({"type": "done", "id": m["id"]})
    elif act == "toggle":
        t["done"] = not t["done"]
        save(todos)
        send({"type": "effect", "do": "refresh", "mode": "todo.todo"})
        send({"type": "done", "id": m["id"], "toast": "done" if t["done"] else "reopened"})
    elif act == "delete":  # the host asked "Delete this todo?" before sending this
        save([x for x in todos if x["id"] != item])
        send({"type": "effect", "do": "refresh", "mode": "todo.todo"})
        send({"type": "done", "id": m["id"], "toast": "deleted"})
    else:
        send({"type": "error", "id": m["id"], "message": f"unknown action {act}"})


def main():
    global DATA
    for line in sys.stdin:
        try:
            m = json.loads(line)
        except ValueError as e:
            print(f"todo: bad line: {e}", file=sys.stderr)
            continue
        kind = m.get("type")
        if kind == "hello":
            DATA = os.path.join(m["dirs"]["data"], "todo.json")
            send({"type": "ready", "v": 1})
        elif kind == "query":
            query(m)
        elif kind == "preview":
            preview(m)
        elif kind == "action":
            action(m)
        elif kind in ("children", "cli"):
            send({"type": "done", "id": m["id"]})
        elif kind == "shutdown":
            return
        # event, cancel, effect_result, editor: nothing to answer


if __name__ == "__main__":
    main()
