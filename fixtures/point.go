package fixtures

import "fmt"

type Point struct {
	X int
	Y int
}

func (p Point) Area() int {
	return p.X * p.Y
}

func (p *Point) Move(dx int) {
	p.X += dx
}

func Parse(input string) (Point, error) {
	var p Point
	_, err := fmt.Sscanf(input, "%d,%d", &p.X, &p.Y)
	return p, err
}
