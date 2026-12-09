import { Link } from "react-router";
import { notes } from "../notes";

export default function Home() {
  return (
    <section>
      <h1>Notes</h1>
      <ul className="notes">
        {notes.map((note) => (
          <li key={note.id}>
            <Link to={`/notes/${note.id}`}>{note.title}</Link>
            <span className="tags">{note.tags.join(", ")}</span>
          </li>
        ))}
      </ul>
    </section>
  );
}
