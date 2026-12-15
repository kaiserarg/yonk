package util

import "strings"

func Helper(s string) string {
	t := strings.TrimSpace(s)
	return strings.ToLower(t)
}

func A() int {
	return 1
}

func B() int {
	return 2
}

func C() int {
	return 3
}
