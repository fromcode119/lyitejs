import { Link, Route, Routes } from "react-router";

export default function Help() {
  return (
    <section>
      <h1>Help</h1>
      <Routes>
        <Route index element={<p>Pick a topic: <Link to="faq">FAQ</Link></p>} />
        <Route path="faq" element={<p>Questions and answers.</p>} />
        <Route path="*" element={<p>No such help topic. <Link to="/help">All topics</Link></p>} />
      </Routes>
    </section>
  );
}
