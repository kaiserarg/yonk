package promql

func extendFloats(floats []FPoint, start, end int64) []FPoint {
	// There are no samples to extend.
	if len(floats) == 0 {
		return floats
	}

	first := floats[0]
	last := floats[len(floats)-1]
	extendStart(first, start)
	extendEnd(last, end)
	return floats
}
