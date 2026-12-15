package server

import (
	"fmt"
	"strings"
	"testing"
	"time"
)

func TestStarts(t *testing.T) {
	name := strings.ToUpper("srv")
	fmt.Println(name, time.Now())
}
