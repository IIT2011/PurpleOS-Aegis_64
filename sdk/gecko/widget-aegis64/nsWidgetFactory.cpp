/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can modify it under the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

#include "nsWidgetFactory.h"

#include "HeadlessClipboard.h"
#include "HeadlessSound.h"
#include "nsComponentManagerUtils.h"
#include "mozilla/WidgetUtils.h"
#include "nsAppShell.h"
#include "nsAppShellSingleton.h"
#include "nsIWidget.h"
#include "nsLookAndFeel.h"

using namespace mozilla;
using namespace mozilla::widget;

NS_IMPL_COMPONENT_FACTORY(nsIClipboard) {
  nsCOMPtr<nsIClipboard> inst = new HeadlessClipboard();
  return inst.forget().downcast<nsISupports>();
}

NS_IMPL_COMPONENT_FACTORY(nsISound) {
  nsCOMPtr<nsISound> inst = new HeadlessSound();
  return inst.forget().downcast<nsISupports>();
}

nsresult nsWidgetAegis64ModuleCtor() { return nsAppShellInit(); }

void nsWidgetAegis64ModuleDtor() {
  WidgetUtils::Shutdown();
  nsLookAndFeel::Shutdown();
  nsAppShellShutdown();
}

// Native windows are headless widgets until the Purple framebuffer
// presentation lands; content renders to offscreen software surfaces.
already_AddRefed<nsIWidget> nsIWidget::CreateTopLevelWindow() {
  return nsIWidget::CreateHeadlessWidget();
}

already_AddRefed<nsIWidget> nsIWidget::CreateChildWindow() {
  return nsIWidget::CreateHeadlessWidget();
}
