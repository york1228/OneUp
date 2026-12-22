export type Toast = {
  id: number;
  text: string;
  warning: boolean;
  undoPath?: string;
};

export function countdown(warning: boolean, finish: () => void) {
  let remaining = warning ? 6000 : 2500;
  let started = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  function resume() {
    if (timer !== undefined) return;
    started = Date.now();
    timer = setTimeout(finish, remaining);
  }
  function pause() {
    if (timer === undefined) return;
    clearTimeout(timer);
    timer = undefined;
    remaining = Math.max(0, remaining - (Date.now() - started));
  }
  resume();
  return { pause, resume };
}
