package main

func Keep(a int) int {
	return a + 1
}

func Body(a int) int {
	return a * 2
}

func Gone() {
	println("bye")
}

func OldName(items []string) string {
	out := strings.Join(items, ",")
	return strings.TrimSpace(out)
}

func Sig(a int) int {
	return a - 1
}
