package store

import "io"

// Store persists values.
type Store interface {
	io.Closer
	// Get returns the value for k.
	Get(k string) (string, error)
	// Put stores v under k.
	Put(k, v string) error
	Delete(k string) error
}
