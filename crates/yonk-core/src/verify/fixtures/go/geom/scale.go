package geom

func (p Point) Scale(k int) Point {
	return Point{p.X * k, p.Y * k}
}

func Double(p Point) Point {
	return p.Scale(2)
}
