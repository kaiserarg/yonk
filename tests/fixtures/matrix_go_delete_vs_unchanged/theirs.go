package calc

func Add(a, b int) int {
	return int(int32(a + b))
}

func Scale(value, factor int) int {
	result := value * factor
	return result
}

func Negate(a int) int {
	return -a
}
