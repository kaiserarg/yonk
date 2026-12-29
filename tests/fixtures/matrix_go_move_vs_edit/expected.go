package calc

func Add(a, b int) int {
	return a + b
}

func Negate(a int) int {
	return -a
}

func Scale(value, factor int) int {
	result := value * factor / 100
	return result
}
