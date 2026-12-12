/** Bounded undo/redo stacks; entries are opaque to the history. */
export class History<T> {
  private undoStack: T[] = [];
  private redoStack: T[] = [];
  constructor(private readonly cap = 200) {}

  push(entry: T): void {
    this.undoStack.push(entry);
    if (this.undoStack.length > this.cap) this.undoStack.shift();
    this.redoStack = [];
  }

  undo(): T | undefined {
    const e = this.undoStack.pop();
    if (e !== undefined) this.redoStack.push(e);
    return e;
  }

  redo(): T | undefined {
    const e = this.redoStack.pop();
    if (e !== undefined) this.undoStack.push(e);
    return e;
  }
}
