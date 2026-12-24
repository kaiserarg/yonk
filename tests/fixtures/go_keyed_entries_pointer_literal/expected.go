package server

type options struct {
	Host string
	Name string
	Mode string
}

var defaults = &options{
	Host: "localhost",
	Name: "yonk",
	Mode: "fast",
}
