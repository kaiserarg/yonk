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
			c.parserOpts.EnableUnquotedUTF8Names = true
			logger.Info("Experimental unquoted UTF-8 names enabled.")
		}
	}
	return nil
}
