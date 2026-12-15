// Package sample is a fixture.
package sample

import (
	"fmt"
	"strings"
)

import "os"

// MaxSize bounds things.
const MaxSize = 10

const (
	A = iota
	B
)

var verbose bool

// Server serves.
type Server struct {
	name string
}

type (
	ID    string
	Alias = int
)

// NewServer builds a Server.
func NewServer(name string) *Server {
	return &Server{name: name}
}

// Name returns the name.
func (s *Server) Name() string {
	return s.name
}

func (s Server) String() string {
	return fmt.Sprintf("server %s", strings.ToUpper(s.name))
}

type Box[T any] struct{ v T }

func (b *Box[T]) Get() T { return b.v }

func init() {
	_ = os.Args
}
