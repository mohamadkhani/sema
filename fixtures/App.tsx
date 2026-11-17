import { Point } from "./Point";

export function App() {
  const p = new Point(1, 2);
  return <div className="app">{p.area()}</div>;
}
