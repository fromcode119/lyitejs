# Card fixture

`expected.html` is the output of React 19.0.0 `renderToString` for `data.json` and this component.
The test renders `main.html` with the same data and requires the same bytes.

```jsx
function Card({ p }) {
  return (
    <article className="card" data-id={p.id}>
      <img src={p.image} alt={p.title} loading="lazy" />
      <h3>{p.title}</h3>
      <p className="price">{p.price} {p.currency}</p>
      {p.tags.length ? <ul>{p.tags.map((t) => <li key={t}>{t}</li>)}</ul> : null}
      <a href={'/p/' + p.id}>Buy "{p.title}" now</a>
    </article>
  );
}

renderToString(<main>{data.products.map((p) => <Card key={p.id} p={p} />)}</main>);
```

React writes `<!-- -->` between text pieces that sit next to each other (`{p.price} {p.currency}`);
the template writes the same marker, so the browser's hydration finds the same text nodes.
