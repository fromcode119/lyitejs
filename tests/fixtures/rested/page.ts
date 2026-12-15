const api = (function () {
  let calls = 0;
  const table = [1, 2, 3];
  class Counter {
    static made = 0;
    total = 0;
    constructor(start = 1) { this.total = start; Counter.made++; }
    add(n: number) { this.total += n; return () => this.total * 2; }
  }
  function* parts(n: number) { for (let i = 0; i < n; i++) yield "p" + i; }
  const twice = (f: (n: number) => number) => (n: number) => f(f(n));
  function lengthOnly(a: string, b: string, c = 1) { return a + b + c; }
  return {
    counter: new Counter(5),
    Counter,
    parts,
    table,
    same: () => table,
    inc: twice((n) => n + 1),
    next: () => ++calls,
    lengthOnly,
  };
})();

const held = api.counter.add(2);

export function page(tag: string): string {
  const again = new api.Counter();
  const list = [...api.parts(3)].join(",");
  const same = api.same() === api.table;
  return [tag, api.next(), held(), again.add(3)(), api.Counter.made, list, same, api.inc(1), api.lengthOnly.length].join("|");
}
