package store

func Get(s string) string {
	return s + ":"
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
