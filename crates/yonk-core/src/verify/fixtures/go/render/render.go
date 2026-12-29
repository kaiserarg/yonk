package render

import (
	"fmt"

	g "example.com/shapes/geom"
)

func Show(p g.Point) string {
	return fmt.Sprint(g.Double(p))
}

func Banner() string {
	return "hi"
}
