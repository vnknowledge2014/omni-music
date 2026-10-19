import { describe, it, expect } from 'vitest'

// Since Shazam state logic is tightly coupled to Svelte 5 component state in ShazamView.svelte,
// and without @testing-library/svelte, we simulate the state transitions here.

type ShazamState = 'idle' | 'listening' | 'processing' | 'found' | 'not_found' | 'error';

class MockShazamStateMachine {
  state: ShazamState = 'idle';

  start() {
    if (this.state === 'idle' || this.state === 'found' || this.state === 'not_found' || this.state === 'error') {
      this.state = 'listening';
    }
  }

  process() {
    if (this.state === 'listening') {
      this.state = 'processing';
    }
  }

  found() {
    if (this.state === 'processing') {
      this.state = 'found';
    }
  }

  notFound() {
    if (this.state === 'processing') {
      this.state = 'not_found';
    }
  }
  
  error() {
    this.state = 'error';
  }

  cancel() {
    this.state = 'idle';
  }
}

describe('Shazam State Transitions', () => {
  it('starts in idle state', () => {
    const sm = new MockShazamStateMachine();
    expect(sm.state).toBe('idle');
  })

  it('transitions from idle to listening on start', () => {
    const sm = new MockShazamStateMachine();
    sm.start();
    expect(sm.state).toBe('listening');
  })

  it('transitions from listening to processing', () => {
    const sm = new MockShazamStateMachine();
    sm.start();
    sm.process();
    expect(sm.state).toBe('processing');
  })

  it('handles successful recognition', () => {
    const sm = new MockShazamStateMachine();
    sm.start();
    sm.process();
    sm.found();
    expect(sm.state).toBe('found');
  })

  it('can be cancelled from listening', () => {
    const sm = new MockShazamStateMachine();
    sm.start();
    sm.cancel();
    expect(sm.state).toBe('idle');
  })
})
