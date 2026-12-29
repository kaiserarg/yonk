package gen

func Max[T int | float64](a, b T) T {
	if a >= b {
		return a
	}
	return b
}
