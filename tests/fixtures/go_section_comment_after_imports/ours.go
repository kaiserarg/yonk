package p

import "os"

func HelperA() int {
	return 1
}

// ---- fixtures

func Load(p string) error {
	_, err := os.Stat(p)
	return err
}
