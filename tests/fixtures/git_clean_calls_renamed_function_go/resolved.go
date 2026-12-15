package store

func keyOf(s string) string {
	return s + ":"
}

func Get(s string) string {
	return keyOf(s)
}

func Len(xs []int) int {
	return len(xs)
}

func First(xs []int) int {
	return xs[0]
}

func Put(s string) string {
	return parseKey(s) + "put"
}
