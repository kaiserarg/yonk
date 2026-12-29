package gen

func Map[T, U any](xs []T, f func(T) U) []U {
	out := make([]U, 0, len(xs))
	for _, x := range xs {
		out = append(out, f(x))
	}
	return out
}

func Filter[T any](xs []T, keep func(T) bool) []T {
	out := make([]T, 0)
	for _, x := range xs {
		if keep(x) {
			out = append(out, x)
		}
	}
	return out
}
