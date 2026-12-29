package main

import "flag"

func main() {
	flag.String("mode", "", "One of: fast, zippy, slow, debug.")
	flag.Parse()
}
