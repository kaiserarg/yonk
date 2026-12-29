package shapes

type Circle struct{ R float64 }

type Square struct{ S float64 }

func (s *Square) String() string {
	return "square"
}
