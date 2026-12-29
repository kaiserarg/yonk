package calc

func Add(a, b int) int {
	return a + b
}

func Scale(value, factor int) int {
	result := value * factor
	return result
}

func Negate(a int) int {
	return -a
}

func Square(a int) int {
	return a * a
}

func Cube(a int) int {
	return a * a * a
}
