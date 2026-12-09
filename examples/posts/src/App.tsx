import { Link, Outlet, RouterProvider, createBrowserRouter, useLoaderData } from "react-router";

type Post = { id: number; title: string; body: string };

const api = import.meta.env.VITE_API as string;

async function postsLoader(): Promise<Post[]> {
  const res = await fetch(`${api}/posts`);
  return res.json();
}

async function postLoader({ params }: { params: { id?: string } }): Promise<Post> {
  const res = await fetch(`${api}/posts/${params.id}`);
  if (!res.ok) throw new Response("No such post", { status: 404 });
  return res.json();
}

const router = createBrowserRouter([
  {
    path: "/",
    Component: Layout,
    children: [
      { index: true, loader: postsLoader, Component: PostList },
      { path: "posts/:id", loader: postLoader, Component: PostView, ErrorBoundary: Missing },
    ],
  },
]);

export default function App() {
  return <RouterProvider router={router} />;
}

function Layout() {
  return (
    <div className="shell">
      <header><Link to="/" className="brand">Posts</Link></header>
      <main><Outlet /></main>
    </div>
  );
}

function PostList() {
  const posts = useLoaderData() as Post[];
  return (
    <section>
      <title>Posts</title>
      <h1>Posts</h1>
      <ul>
        {posts.map((post) => (
          <li key={post.id}><Link to={`/posts/${post.id}`}>{post.title}</Link></li>
        ))}
      </ul>
    </section>
  );
}

function PostView() {
  const post = useLoaderData() as Post;
  return (
    <article>
      <title>{post.title}</title>
      <meta name="description" content={post.body} />
      <h1>{post.title}</h1>
      <p>{post.body}</p>
    </article>
  );
}

function Missing() {
  return <p>No such post. <Link to="/">All posts</Link></p>;
}
