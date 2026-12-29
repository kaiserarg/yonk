package calc

func Add(a, b int) int {
	return a + b
}

//go:noinline
func Fib(n int) int {
	if n <= 1 {
		return n
	}
	return Fib(n-1) + Fib(n-2)
}
