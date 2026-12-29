package head

func (a *appender) commitSamples(acc *context) {
	for _, s := range a.samples {
		series := a.series(s.Ref)
		ok, chunkCreated := series.append(s.T, s.V)
		if ok {
			acc.inOrder++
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
