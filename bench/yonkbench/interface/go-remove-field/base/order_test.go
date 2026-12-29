package bench

import "testing"

func TestSummary(t *testing.T) {
	if got := (Order{ID: 7}).Summary(); got != "#7" {
		t.Fatalf("Summary() = %q", got)
	}
}
