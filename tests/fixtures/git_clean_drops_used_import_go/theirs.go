package server

import (
	"fmt"
	"strings"
	"testing"
	"time"
	"unicode"
)

func TestStarts(t *testing.T) {
	name := strings.ToUpper("srv")
	fmt.Println(name, time.Now())
}

func TestTrims(t *testing.T) {
	s := strings.TrimFunc(" x ", unicode.IsSpace)
	fmt.Println(s)
}
