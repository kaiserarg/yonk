package gen

func Max[T int | float64](a, b T) T {
	if b < a {
		return a
	}
	return b
}
