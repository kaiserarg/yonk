package colors

// Palette entries.
const (
	Red  = "#f00"
	Blue = "#00f"
	Green = "#0f0"
	Pink = "#f0f"
)

var (
	defaultColor = Red
	darkMode     = false
	contrast     = 1.0
)

type (
	Name string
	Hex  = string
	RGB  [3]uint8
	HSL  [3]float64
)

func Lookup(n Name) Hex {
	return Hex(n)
}
