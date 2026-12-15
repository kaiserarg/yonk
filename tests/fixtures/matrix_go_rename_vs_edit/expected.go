package calc

func Add(a, b int) int {
	return a + b
}

func MultiplyBy(value, factor int) int {
	result := value * factor / 100
	return result
}

func Negate(a int) int {
	return -a
}
