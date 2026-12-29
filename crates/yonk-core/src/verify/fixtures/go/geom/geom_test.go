package geom

import "testing"

func TestAdd(t *testing.T) {
	if Add(Point{1, 1}, Point{2, 2}).X != 3 {
		t.Fatal("add")
	}
}
