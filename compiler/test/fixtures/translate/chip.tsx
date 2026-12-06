export const label = 'chip';

export function Chip({ text }: { text: string }) {
  return <span className="chip">{text}</span>;
}
