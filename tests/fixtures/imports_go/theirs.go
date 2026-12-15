package report

import (
	"fmt"
	"os"
	"path/filepath"
)

func Read(p string) (string, error) {
	b, err := os.ReadFile(p)
	if err != nil {
		return "", fmt.Errorf("read %s: %w", p, err)
	}
	return string(b), nil
}

func Abs(p string) (string, error) {
	return filepath.Abs(p)
}
