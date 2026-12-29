package server

import (
	"fmt"
	"strings"
)

func Name(s string) string {
	return fmt.Sprintf("server-%s", strings.ToLower(s))
}
