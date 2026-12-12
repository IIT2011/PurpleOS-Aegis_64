/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

#ifndef widget_aegis64_nsWidgetFactory_h
#define widget_aegis64_nsWidgetFactory_h

#include "nsID.h"
#include "nscore.h"

class nsISupports;

nsresult nsAppShellConstructor(const nsIID& iid, void** result);

nsresult nsWidgetAegis64ModuleCtor();
void nsWidgetAegis64ModuleDtor();

#endif  // defined widget_aegis64_nsWidgetFactory_h
