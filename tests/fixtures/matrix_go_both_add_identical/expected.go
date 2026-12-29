package calc

func Add(a, b int) int {
	return int(int32(a + b))
}

func Scale(value, factor int) int {
	result := value * factor
	return result
}

func Clamp(x, lo, hi int) int {
	return min(max(x, lo), hi)
}

func Negate(a int) int {
	return -a
}
