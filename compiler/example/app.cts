// A small app as its server renders it: a notes site with a shared header, a list of posts and a footer. Written
// with createElement so it runs without a build step.
/* eslint-disable @typescript-eslint/no-require-imports, @typescript-eslint/no-explicit-any */
const React = require('react');
const { renderToString } = require('react-dom/server');
const h = React.createElement;

const WEEK = 7 * 24 * 3600 * 1000;

const Site = React.createContext({ name: '', links: [] as any[] });

function Header() {
  const site = React.useContext(Site);
  const id = React.useId();
  return h('header', { 'aria-labelledby': id },
    h('a', { href: '/', id }, site.name),
    h('nav', null, site.links.map((l: any) => h('a', { key: l.href, href: l.href }, l.label))));
}

class Card extends React.Component<{ post: any }> {
  render() {
    const { post } = this.props;
    return h('article', { className: `card card-${post.kind}` },
      h('img', { src: post.image, alt: post.title, width: 320, height: 180 }),
      h('h2', null, post.title),
      // Reads the clock: shown for a week after the post's date.
      Date.now() < Date.parse(post.date) + WEEK ? h('em', { className: 'new' }, 'New') : null,
      h('p', null, post.summary),
      h('span', { className: 'meta' }, post.minutes, ' min read'),
      // Counts the summary it also shows: the count is computed from the text, so this card is a computed part.
      h('small', null, `${post.summary.length} characters`));
  }
}

/** Changes the text it shows, so it cannot be a slot: the compiler makes it a computed part. */
function Shout({ text }: { text: string }) {
  return h('strong', { className: 'shout' }, text.toUpperCase());
}

function Sort({ value }: { value: string }) {
  return h('select', { name: 'sort', defaultValue: value },
    h('option', { value: 'new' }, 'Newest'),
    h('option', { value: 'old' }, 'Oldest'));
}

function Page({ data }: { data: any }) {
  return h(Site.Provider, { value: data.site },
    h(Header),
    h('main', null,
      h('h1', null, data.page.title),
      h(Shout, { text: data.page.tagline }),
      h(Sort, { value: data.page.sort }),
      h('ul', { className: 'posts' }, data.posts.map((p: any) => h('li', { key: p.slug }, h(Card, { post: p })))),
      h('textarea', { name: 'note', defaultValue: data.page.note })),
    h(React.Suspense, { fallback: h('p', null, 'Loading') },
      h('footer', null, '© ', data.site.name, ' · ', data.page.footer)));
}

module.exports = {
  render(data: any): string {
    return renderToString(h(Page, { data }));
  },
};
