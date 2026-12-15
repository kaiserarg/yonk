package main

import "flag"

func main() {
	flag.String("mode", "", "One of: fast, slow, debug.")
	flag.Parse()
}
