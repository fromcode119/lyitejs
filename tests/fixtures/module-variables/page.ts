// Variables of a module, written from functions as a tokenizer keeps its place in them: before and after they have
// their value, in every form an assignment has. Node's answer for `walked` and `closed` is in `tests/module_variables.rs`.
import { place, step, reset, read } from './state.ts';

let first = start();
let total = 0;
let text = '';
let held: { next?: unknown; at: number } | null = { at: 1 };
let fallback: number | undefined;
var hoisted = 1;

function start() {
  return { at: 7 }.at;
}

export function walked(): string {
  const out: unknown[] = [first];
  first = 2;
  out.push(first, (first = first + 1), first);
  for (let i = 0; i < 1000; i++) {
    total += i;
    total++;
    text = text + (i % 10);
  }
  out.push(total, text.length, text.slice(-3));
  fallback ??= 4;
  fallback ||= 5;
  fallback &&= 6;
  hoisted = hoisted * 10;
  [first, total] = [total, first];
  ({ at: hoisted } = { at: hoisted + 1 });
  out.push(fallback, hoisted, first, total);
  reset(3);
  step();
  step();
  out.push(place, read());
  return out.join(' ');
}

export function closed(): string {
  // What the variable held names itself: it is let go of while the new value is written.
  for (let i = 0; i < 50; i++) {
    const next: { next?: unknown; at: number } = { at: i };
    next.next = [held, () => next];
    held = next;
  }
  const last = held!.at;
  held = null;
  let failed = '';
  try {
    total = (() => {
      throw new Error('no');
    })();
  } catch (e) {
    failed = (e as Error).message;
  }
  return [last, held, failed, typeof total].join(' ');
}
