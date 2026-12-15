export let place = 0;
let steps = 0;

export function reset(to: number) {
  place = to;
}

export function step() {
  place = place + ++steps;
}

export function read(): string {
  return `${steps}/${place}`;
}
