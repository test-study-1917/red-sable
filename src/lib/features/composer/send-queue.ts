export type SendOperation<T> = (isLive: () => boolean) => Promise<T>;

export class SendQueue {
  private readonly tails = new Map<string, Promise<void>>();
  private disposed = false;

  private live = (): boolean => !this.disposed;

  enqueue<T>(operation: SendOperation<T>, roomId = ''): Promise<T | undefined> {
    const previous = this.tails.get(roomId) ?? Promise.resolve();
    const result = previous.then(() => (this.disposed ? undefined : operation(this.live)));
    const release = () => {
      if (this.tails.get(roomId) === tail) this.tails.delete(roomId);
    };
    const tail = result.then(release, release);
    this.tails.set(roomId, tail);
    return result;
  }

  dispose(): void {
    this.disposed = true;
  }
}
