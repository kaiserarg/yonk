//go:build linux || freebsd

package sys

func Name() string {
	return "linux"
}
