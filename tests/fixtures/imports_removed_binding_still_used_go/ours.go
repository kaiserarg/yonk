package server

import (
	"fmt"
)

func Name(s string) string {
	return fmt.Sprintf("server-%s", s)
}
