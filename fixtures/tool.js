export function greet(name) {
  return `Hello, ${name}`;
}

export const answer = () => 42;

class Counter {
  constructor() {
    this.count = 0;
  }

  increment() {
    this.count += 1;
    return this.count;
  }
}
