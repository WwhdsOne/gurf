//go:build audit

package model

const Waiting State = 1

func (Result[T]) Error() string { return "audit" }
