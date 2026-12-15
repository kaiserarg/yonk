package server

import (
	"fmt"
	"os"
	"strings"
)

func Name(s string) string {
	return fmt.Sprintf("server-%s", strings.ToLower(s))
}

func Host() string {
	return strings.TrimSpace(os.Getenv("HOST"))
}
