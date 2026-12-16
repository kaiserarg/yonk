package promql

func extendFloats(floats []FPoint, start, end int64) []FPoint {
	first := floats[0]
	last := floats[len(floats)-1]
	extendStart(first, start)
	extendEnd(last, end)
	return floats
}
