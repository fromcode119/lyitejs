// A page that uses what real apps use and React renders in its own particular way: legacy decorators and class
// fields, accessors, destructuring assignment, lazy components and Suspense, the tags React 19 moves before the
// tree, regular expressions with lookaround, and dates as databases write them.
import * as React from 'react';
import { renderToString } from 'react-dom/server';
import { Chip, label } from './chip';
import { registered } from './registry';
import type { Shape } from './only-types';

function prop(target: object, key: string) {
  Object.defineProperty(target, key, { get(this: { props: Record<string, unknown> }) { return this.props[key]; } });
}

function shout(_target: object, _key: string, descriptor: PropertyDescriptor): PropertyDescriptor {
  const method = descriptor.value as (...args: unknown[]) => unknown;
  return { ...descriptor, value(this: unknown, ...args: unknown[]) { return String(method.apply(this, args)).toUpperCase(); } };
}

function named(name: string) {
  return <T extends { displayName?: string }>(target: T): T => {
    target.displayName = name;
    return target;
  };
}

class Counted<P> extends React.Component<P> {
  doubled = 0;
  set count(value: number) { this.doubled = value * 2; }
  get count(): number { return this.doubled / 2; }
}

@named('Card')
class Card extends Counted<{ title: string; items: string[] }> {
  static displayName?: string;
  @prop title!: string;
  // Assigned through the setter above, as TypeScript compiles a field without `useDefineForClassFields`.
  count = 21;

  @shout heading(): string {
    return this.title;
  }

  render() {
    const items = [...this.props.items];
    [items[0], items[items.length - 1]] = [items[items.length - 1], items[0]];
    let first = '';
    ({ first = 'none' } = { first: items[0] } as { first?: string });
    return (
      <section>
        <h2>{this.heading()}</h2>
        <ul>{items.map((item) => <li key={item}>{item}</li>)}</ul>
        <p>{Card.displayName} {this.doubled} {this.count} {first}</p>
      </section>
    );
  }
}

// `arguments` is made only for a function that reads it, an arrow inside included; a spread keeps key order and
// runs getters.
function counted(..._items: unknown[]): string {
  const read = () => arguments.length;
  return `${read()}`;
}
const shape: Shape = { label: 'shape' };
const spreadKeys = (o: object) => Object.keys({ ...o }).join(',');
const withGetter = { get lazy() { return 'got'; }, b: 1, 2: 'two', a: 2 };

const Pending = React.lazy(() => new Promise<{ default: React.ComponentType }>(() => {}));
const BOLD = /\*\*(?=\S)(.+?)(?<=\S)\*\*/g;

function App({ data }: { data: { title: string; image: string; items: string[]; body: string; publishedAt: string } }) {
  const shared = { label };
  const when = new Date(data.publishedAt);
  return (
    <main>
      <title>{data.title}</title>
      <meta name="description" content={data.title} />
      text<link rel="canonical" href="/page" />after
      <img src={data.image} alt="" />
      <img src="later.png" loading="lazy" alt="" />
      <picture><img src="inside.png" alt="" /></picture>
      <Card title={data.title} items={data.items} />
      <Chip text={shared.label} />
      <p>{data.body.replace(BOLD, '[$1]')}</p>
      <time dateTime={when.toISOString()}>{when.getUTCDate()}</time>
      <p>{registered.join(',')} {shape.label}</p>
      <p>{counted(...data.items)} {spreadKeys(withGetter)} {({ ...withGetter }).lazy} {[...Object.entries(withGetter)].map(([k, v]) => `${k}=${v}`).join(';')}</p>
      <React.Suspense fallback={<i>loading</i>}><Pending /></React.Suspense>
      <React.Suspense fallback={null}><b>ready</b></React.Suspense>
    </main>
  );
}

export function page(data: Parameters<typeof App>[0]['data']): string {
  return renderToString(<App data={data} />);
}
