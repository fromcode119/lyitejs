import { useState } from "react";
import { Link, useParams } from "react-router";
import { notes } from "../notes";

export default function NoteView() {
  const { id } = useParams();
  const note = notes.find((n) => n.id === id);
  const [likes, setLikes] = useState(0);
  if (!note) return <p>No such note. <Link to="/">Back</Link></p>;
  return (
    <article>
      <h1>{note.title}</h1>
      <p>{note.body}</p>
      <button onClick={() => setLikes(likes + 1)}>Like ({likes})</button>
      <p><Link to="/">All notes</Link></p>
    </article>
  );
}
