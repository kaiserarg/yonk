package geom

type Point struct {
	X, Y int
}

func Add(a, b Point) Point {
	return Point{a.X + b.X, a.Y + b.Y}
}

func Origin() Point {
	return Point{}
}
