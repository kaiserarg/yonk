package main

import "flag"

func main() {
	flag.String("mode", "", "One of: fast, eager, slow, debug.")
	flag.Parse()
}
