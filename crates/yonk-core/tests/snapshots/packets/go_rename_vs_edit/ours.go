package calc

func Add(a, b int) int {
	return a + b
}

func MultiplyBy(value, factor int) int {
	if factor == 0 {
		return 0
	}
	result := value * factor * 10
	if result < 0 {
		return -result
	}
	return result
}

func Double(v int) int {
	return MultiplyBy(v, 2)
}
