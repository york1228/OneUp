export type Toast = {
  id: number;
  text: string;
  warning: boolean;
  undoPath?: string;
  count?: number;
};

export function countdown(warning: boolean, finish: () => void) {
  let remaining = warning ? 6000 : 2000;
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

export function enqueue(old: Toast[], next: Toast[]) {
  return next.reduce((stack, item) => {
    const category = (t: Toast) =>
      t.warning
        ? t.text
        : t.count
          ? "确认"
          : t.undoPath
            ? "忽略"
            : t.text.startsWith("已保存 ")
              ? "保存"
              : t.text;
    const prev = stack.find((t) => category(t) === category(item));
    if (prev?.count && item.count) {
      const count = prev.count + item.count;
      item = { ...item, count, text: "已确认 " + count + " 款软件" };
    }
    return [...stack.filter((t) => category(t) !== category(item)), item].slice(
      -2,
    );
  }, old);
}
