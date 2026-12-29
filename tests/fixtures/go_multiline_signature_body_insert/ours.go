package promql

func extendFloats(
	floats []FPoint,
	startTimestamps []int64,
	start int64,
	end int64,
	lookbackStart int64,
) []FPoint {
	first := floats[0]
	last := floats[len(floats)-1]
	extendStart(first, startTimestamps, start, lookbackStart)
	extendEnd(last, startTimestamps, end)
	return floats
}
