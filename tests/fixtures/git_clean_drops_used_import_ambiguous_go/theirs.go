package p

import (
	"fmt"
	"strings"
)

func init() {
	a()
	b()
	c()
	d()
}

func Up(s string) string {
	return strings.ToUpper(s)
}

func Hi() {
	fmt.Println("hi")
}

func Low(s string) string {
	return strings.ToLower(s)
}
