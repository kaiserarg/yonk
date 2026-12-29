package p

import "os"

// ---- fixtures

func Load(p string) error {
	_, err := os.Stat(p)
	return err
}
