package views

import "example.org/deeptypes/history"

type Series[T any] = history.Versions[T]
type Journal[T any] = history.Head[Series[T]]
type Archive[T any] = Journal[T]

type Branch[T any] struct{ *history.Timeline[T] }
type Current[T any] struct{ Branch[T] }

type Healthy struct{ Current[error] }

func (Healthy) Read() bool { return true }

type Serial uint
