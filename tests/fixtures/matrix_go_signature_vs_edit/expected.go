package calc

func Add(a, b int) int {
	return a + b
}

func Area(w, h int64) int64 {
	a := max(w*h, 0)
	return a
}

func Negate(a int) int {
	return -a
}
