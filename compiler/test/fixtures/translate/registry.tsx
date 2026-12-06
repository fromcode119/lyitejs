// A module whose top-level statements fill what it exports, as a registry filled when the module loads.
export const registered: string[] = [];
for (const name of ['first', 'second']) {
  registered.push(name);
}
if (registered.length > 1) {
  registered.push('many');
}
registered.push('done');
