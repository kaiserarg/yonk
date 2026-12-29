package p

import "os"

func HelperB() int {
	return 2
}

// ---- fixtures

func Load(p string) error {
	_, err := os.Stat(p)
	return err
}
