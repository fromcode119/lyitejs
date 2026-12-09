import { Link, NavLink, Route, Routes } from "react-router";
import Home from "./pages/Home";
import NoteView from "./pages/NoteView";
import About from "./pages/About";
import Help from "./pages/Help";

export default function App() {
  return (
    <div className="shell">
      <header>
        <Link to="/" className="brand">Notes</Link>
        <nav>
          <NavLink to="/">Notes</NavLink>
          <NavLink to="/about">About</NavLink>
        </nav>
      </header>
      <main>
        <Routes>
          <Route index element={<Home />} />
          <Route path="notes/:id" element={<NoteView />} />
          <Route path="about" element={<About />} />
          <Route path="help/*" element={<Help />} />
          <Route path="*" element={<p>Nothing here. <Link to="/">Back to the notes</Link></p>} />
        </Routes>
      </main>
    </div>
  );
}
