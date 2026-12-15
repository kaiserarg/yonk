package head

func (a *appender) commitFloats(b *batch, acc *context) {
	for _, s := range b.floats {
		series := a.series(s.Ref)
		newlyStale := !isStale(series.lastValue) && isStale(s.V)
		staleToNonStale := isStale(series.lastValue) && !isStale(s.V)
		ok, chunkCreated := series.append(s.T, s.V)
		if ok {
			acc.inOrder++
			if newlyStale {
				a.numStaleSeries.Inc()
			}
			if staleToNonStale {
				a.numStaleSeries.Dec()
			}
		}
		if chunkCreated {
			acc.chunks++
		}
	}
}

func (a *appender) commitMetadata() {
	for _, m := range a.metadata {
		a.store(m)
	}
}
