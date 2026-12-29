package main

import (
	"log/slog"

	"github.com/prometheus/prometheus/promql/parser"
)

type flagConfig struct {
	featureList []string
	parserOpts  parser.Options
	web         webOptions
}

type webOptions struct {
	ConvertOTLPDelta bool
}

func (c *flagConfig) setFeatureListOptions(logger *slog.Logger) error {
	for _, o := range c.featureList {
		switch o {
		case "promql-experimental-functions":
			c.parserOpts.EnableExperimentalFunctions = true
			logger.Info("Experimental PromQL functions enabled.")
		case "promql-unquoted-utf8-names":
			logger.Warn("This option for --enable-feature is now permanently enabled and therefore a no-op.", "option", o)
		case "otlp-deltatocumulative":
			c.web.ConvertOTLPDelta = true
			logger.Warn("This option for --enable-feature is deprecated. Use otlp-native-delta-ingestion instead.", "option", o)
		}
	}
	return nil
}
