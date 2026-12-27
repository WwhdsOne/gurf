package queue

type Queue struct {
	pending chan error
}

func New() *Queue {
	return &Queue{pending: make(chan error, 1)}
}

func (q *Queue) Close() error {
	close(q.pending)
	return nil
}

// Poll returns the pending error and whether one was available.
func (q *Queue) Poll() (error, bool) {
	select {
	case err := <-q.pending:
		return err, true
	default:
		return nil, false
	}
}
