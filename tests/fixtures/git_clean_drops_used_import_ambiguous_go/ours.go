package p

import (
	"fmt"
)

func init() {
	a()
	b()
	c()
	z()
}

func init() {
	a()
	b()
	c()
	d()
}

func Up(s string) string {
	return s
}

func Hi() {
	fmt.Println("hi")
}
