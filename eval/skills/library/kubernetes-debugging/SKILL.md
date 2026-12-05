---
name: kubernetes-debugging
description: "Debug Kubernetes workloads: pods in CrashLoopBackOff, pending pods, image pull errors, logs, events, exec into containers."
metadata:
  tags: kubernetes, k8s, kubectl, pods, containers
---

# Kubernetes debugging

## Look
`kubectl get pods -A`, `kubectl describe pod NAME`, `kubectl get events --sort-by=.lastTimestamp`
## CrashLoopBackOff
`kubectl logs NAME --previous`
## Pending
Insufficient resources or unbound PVC: check `describe` events.
## ImagePullBackOff
Wrong tag or missing pull secret.
