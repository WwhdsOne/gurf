package history

type Node[T any] struct {
	Previous *Node[T]
	Value    T
}

func (n *Node[V]) Read() V { return n.Value }

type Head[T any] = *Node[T]
type Versions[T any] = map[string][]Head[T]

type Timeline[T any] struct {
	*Timeline[T]
	*Node[T]
}

func Latest[T any](n *Node[map[string][]*Node[T]], key string) T {
	return n.Read()[key][0].Read()
}

func Resume[T any](n *Node[Head[T]]) T { return n.Read().Read() }

type Reason struct{ Message string }

func (r Reason) Error() string { return r.Message }

type Failure struct {
	*Failure
	Reason
}

func Problem() *Failure { return &Failure{Reason: Reason{"missing revision"}} }
