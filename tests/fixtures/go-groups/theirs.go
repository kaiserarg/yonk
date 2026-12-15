package colors

// Palette entries.
const (
	Red  = "#f00"
	Blue = "#00f"
	Pink = "#f0f"
)

var (
	defaultColor = Red
	contrast     = 1.0
)

type (
	Name string
	Hex  = string
	HSL  [3]float64
)

func Lookup(n Name) Hex {
	return Hex(n)
}
