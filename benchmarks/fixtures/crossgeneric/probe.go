package client

import (
	"example.org/crossgeneric/adapter"
	"example.org/crossgeneric/store"
)

type problem struct{ error }

type label struct{ problem }

type grade[T any] = store.Cell[T]

func probe(e error, nested adapter.Fault, a grade[error], c store.Cell[label]) {
	store.New(e).Read()
	store.New(nested).Read()
	c.Read()
	a.Read()
	v := store.New(uint64(9))
	_ = uint64(v.Value)
	_ = uint64(store.New(uint64(9)).Read())
	_ = int(store.New(3.14).Read())
	_ = float64(store.New(3.14).Read())
}
