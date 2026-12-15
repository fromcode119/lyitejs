/** Text built piece by piece while other places hold it as it was; `held` is every one of them. */
export function grown(): string {
  const piece = 'a piece of тext 😀 ';
  let out = '';
  const held: string[] = [];
  for (let i = 0; i < 400; i += 1) {
    if (i % 50 === 0) held.push(out);
    out += piece;
    if (i % 90 === 0) out += out;
    if (i % 70 === 0) out += i;
  }
  return sum([out, ...held]);
}

/** The same with the text in a variable a function closes over, and one the right side changes. */
export function closed(): string {
  let out = '';
  const held: Array<() => string> = [];
  const add = (text: string): string => (out += text);
  for (let i = 0; i < 400; i += 1) {
    const was = add('a piece of тext 😀 ');
    if (i % 50 === 0) held.push(() => was);
  }
  const reset = (): string => { out = 'again'; return '!'; };
  const before = out;
  out += reset();
  const changed = out === before + '!';
  let failed = '';
  try { out += fail(); } catch { failed = String(out.length); }
  const found = /(\S+) (😀)/g; const at: number[] = [];
  let m: RegExpExecArray | null;
  while ((m = found.exec(out)) && at.length < 500) { at.push(m.index, found.lastIndex); out += 'x'; }
  return [sum([out, ...held.map((f) => f())]), changed, failed, sum(at.map(String))].join(' ');
}

function fail(): string { throw new Error('no text'); }

function sum(texts: string[]): string {
  let h = 7; let n = 0;
  for (const t of texts) { n += t.length; for (let i = 0; i < t.length; i += 1) h = (h * 31 + t.charCodeAt(i)) % 1000000007; }
  return `${texts.length} ${n} ${h}`;
}
