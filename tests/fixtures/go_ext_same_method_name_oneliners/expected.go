package shapes

type Circle struct{ R float64 }
type Square struct{ S float64 }

func (c Circle) Area() float64 { return 3.14159 * c.R * c.R }
func (s Square) Area() float64 { return s.S * s.S * 1.0 }
func (c Circle) Name() string  { return "circle" }
