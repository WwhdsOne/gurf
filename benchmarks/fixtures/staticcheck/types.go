package sample

type Labels map[string]any
type Label string
type Inner struct{ Value string }
type Outer struct{ *Inner }

// Deprecated: Use Current instead.
func Former() string { return "former" }

func Current() string { return "current" }
