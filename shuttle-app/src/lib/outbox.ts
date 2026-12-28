/** Mail waiting out the "Undo send" time, and mail on its way, per conversation. */
export interface Outgoing {
  phase: 'held' | 'sending';
  /** When a held mail leaves, in ms since the epoch. */
  at: number;
}

export function createOutbox(onchange: (items: Record<string, Outgoing>) => void) {
  const items = new Map<string, Outgoing & { timer?: ReturnType<typeof setTimeout>; undone?: () => void }>();
  const publish = () => onchange(Object.fromEntries([...items].map(([id, i]) => [id, { phase: i.phase, at: i.at }])));

  /** Resolves true once delivered through `send`, false when the person took it back. */
  function submit(id: string, seconds: number, send: () => Promise<void>): Promise<boolean> {
    if (items.has(id)) return Promise.resolve(false);
    return new Promise((resolve, reject) => {
      const run = () => {
        items.set(id, { phase: 'sending', at: Date.now() });
        publish();
        const done = () => {
          items.delete(id);
          publish();
        };
        send().then(
          () => {
            done();
            resolve(true);
          },
          (e) => {
            done();
            reject(e);
          }
        );
      };
      if (seconds <= 0) return run();
      items.set(id, {
        phase: 'held',
        at: Date.now() + seconds * 1000,
        timer: setTimeout(run, seconds * 1000),
        undone: () => resolve(false),
      });
      publish();
    });
  }

  function undo(id: string): boolean {
    const item = items.get(id);
    if (item?.phase !== 'held') return false;
    clearTimeout(item.timer);
    items.delete(id);
    publish();
    item.undone?.();
    return true;
  }

  return { submit, undo, busy: (id: string) => items.has(id) };
}
