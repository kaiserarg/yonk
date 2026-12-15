package main

func Keep(a int) int {
	return a + 1
}

func Body(a int) int {
	return a * 3
}

func NewName(items []string) string {
	out := strings.Join(items, ",")
	return strings.TrimSpace(out)
}

func Sig(a int, b int) int {
	return a - 1
}

func Fresh() string {
	return "hi"
}
