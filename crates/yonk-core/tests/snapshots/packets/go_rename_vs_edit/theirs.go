package calc

func Add(a, b int) int {
	return a + b
}

func Scale(value, factor int) int {
	if factor == 0 {
		return 0
	}
	result := value * factor / 100
	if result < 0 {
		return -result
	}
	return result
}

func Double(v int) int {
	return Scale(v, 2)
}
