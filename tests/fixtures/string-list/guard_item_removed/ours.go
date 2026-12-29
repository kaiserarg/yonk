package main

import "flag"

func main() {
	flag.String("mode", "", "One of: fast, debug.")
	flag.Parse()
}
