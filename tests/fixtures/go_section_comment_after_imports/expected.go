package p

import "os"

func HelperA() int {
	return 1
}

func HelperB() int {
	return 2
}

// ---- fixtures

func Load(p string) error {
	_, err := os.Stat(p)
	return err
}
