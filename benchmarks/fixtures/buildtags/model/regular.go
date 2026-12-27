//go:build !audit

package model

const Done State = 2

func (Fallback) Error() string { return "regular" }
