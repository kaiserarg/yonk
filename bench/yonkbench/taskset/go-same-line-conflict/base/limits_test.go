package limits

import "testing"

func TestPositive(t *testing.T) {
	if DefaultPageSize() <= 0 {
		t.Fatal("page size")
	}
}
