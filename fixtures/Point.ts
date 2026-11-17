export interface Shape {
  name: string;
  area(): number;
}

export class Point implements Shape {
  x: number;
  y: number;

  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }

  area(): number {
    return this.x * this.y;
  }
}

export function parse(input: string): number {
  return Number(input);
}
